//! The 2D overlay pass: command lists, CPU geometry and the wgpu draw stage.
//!
//! The pass paints after the 3D scene's post chain, directly into the display
//! target. Its commands mirror `rbx-gui`'s draw list without depending on the
//! GUI crate; [`OverlayDrawList`] is the integration seam.
//!
//! Colours are premultiplied. When the target format has no sRGB suffix (the
//! backend's `Rgba8Unorm` display target), the fragment stage sRGB-encodes the
//! output because the 3D display pass stored encoded values there. An sRGB
//! target receives linear values and encodes in hardware.

mod draw_list;
mod geometry;
mod pass;

pub use draw_list::{
    ImageHandle, OverlayBorderStrokePosition, OverlayClip, OverlayClipCommand, OverlayClipId,
    OverlayClipShape, OverlayCommand, OverlayCornerRadii, OverlayDrawList, OverlayGradient,
    OverlayGradientKind, OverlayGradientPaint, OverlayImage, OverlayLineJoin, OverlayMark,
    OverlayRect, OverlayResample, OverlayRotatedRect, OverlayStroke, OverlayStrokeSizing,
    OverlayText, OverlayTextDirection, OverlayTextRun, OverlayTextStroke, OverlayTextStyle,
    OverlayTileMode,
};
pub use geometry::{OverlayFrame, OverlayTextures};
pub use pass::OverlayPass;

use crate::text::{GlyphCache, TextError};

/// A prepared overlay frame and the glyph cache it was built from.
///
/// The renderer uploads the cache's atlas when its generation changed and
/// then encodes [`OverlayFrame`] after the 3D display pass. Prepare the frame
/// for the same viewport size passed to the render call.
#[derive(Debug, Clone, Copy)]
pub struct OverlaySubmission<'a> {
    /// CPU geometry resolved from an [`OverlayDrawList`].
    pub frame: &'a OverlayFrame,
    /// Glyphs and atlas used while the frame was prepared.
    pub glyphs: &'a GlyphCache,
}

/// Why overlay geometry could not be built or drawn.
#[derive(Debug, Clone, PartialEq)]
pub enum OverlayError {
    /// A clip command referenced a region the list does not contain.
    ClipOutOfRange {
        /// The requested region index.
        clip: usize,
        /// The number of regions in the list.
        clips: usize,
    },
    /// The overlay viewport was empty or not finite.
    InvalidViewport {
        /// Requested width.
        width: f32,
        /// Requested height.
        height: f32,
    },
    /// An image command declared a zero or non-finite texture size.
    InvalidTextureSize {
        /// The image texture handle.
        texture: ImageHandle,
    },
    /// An uploaded image does not match its declared pixel size.
    ImageDataSize {
        /// The image texture handle.
        texture: ImageHandle,
        /// Required byte count, `width * height * 4`.
        expected: usize,
        /// Supplied byte count.
        actual: usize,
    },
    /// A texture exceeds the device's maximum two-dimensional size.
    TextureTooLarge {
        /// Requested width.
        width: u32,
        /// Requested height.
        height: u32,
    },
    /// The draw list references an image texture the frame did not supply.
    MissingImage {
        /// The image texture handle.
        texture: ImageHandle,
    },
    /// Text commands were submitted without uploading a glyph atlas.
    MissingGlyphAtlas,
    /// The target format cannot be used for a colour attachment pipeline.
    UnsupportedTargetFormat {
        /// Debug form of the format.
        format: String,
    },
    /// Glyph rasterisation or atlas insertion failed.
    Text(TextError),
}

impl std::fmt::Display for OverlayError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ClipOutOfRange { clip, clips } => {
                write!(
                    formatter,
                    "clip region {clip} is outside the {clips} regions"
                )
            }
            Self::InvalidViewport { width, height } => {
                write!(formatter, "overlay viewport {width}x{height} is not usable")
            }
            Self::InvalidTextureSize { texture } => {
                write!(
                    formatter,
                    "image texture {} has no usable pixel size",
                    texture.0
                )
            }
            Self::ImageDataSize {
                texture,
                expected,
                actual,
            } => write!(
                formatter,
                "image texture {} needs {expected} bytes, got {actual}",
                texture.0
            ),
            Self::TextureTooLarge { width, height } => {
                write!(
                    formatter,
                    "texture size {width}x{height} exceeds the device limit"
                )
            }
            Self::MissingImage { texture } => {
                write!(formatter, "image texture {} was not supplied", texture.0)
            }
            Self::MissingGlyphAtlas => write!(formatter, "no glyph atlas was uploaded"),
            Self::UnsupportedTargetFormat { format } => {
                write!(formatter, "overlay target format {format} is unsupported")
            }
            Self::Text(error) => write!(formatter, "text error: {error}"),
        }
    }
}

impl std::error::Error for OverlayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Text(error) => Some(error),
            _ => None,
        }
    }
}

impl From<TextError> for OverlayError {
    fn from(error: TextError) -> Self {
        Self::Text(error)
    }
}
