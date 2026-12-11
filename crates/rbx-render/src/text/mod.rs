//! System-font discovery, font matching, glyph rasterisation and the
//! deterministic glyph atlas consumed by the 2D overlay.
//!
//! The crate bundles no font files. [`crate::text::SystemFonts`] loads the
//! platform font set through `fontdb` and matches a requested family, weight
//! and italic style against it. The fallback chain is documented on
//! [`crate::text::SystemFonts::from_database`]. Rasterisation uses `ab_glyph`,
//! a pure-Rust outline rasteriser.
//!
//! [`crate::text::TextMetrics`] has the same call shape as `rbx-gui`'s
//! `FontMetrics` trait (`advance(cluster, style)`); the integration layer
//! adapts it because `rbx-render` and `rbx-gui` are independent peers. Every
//! public type here is dom-independent and deterministic for a fixed font
//! set.

mod atlas;
mod cache;
mod fonts;

pub use atlas::{AtlasEntry, FontSizeKey, GlyphAtlas, GlyphKey, GlyphKeyKind, RasterGlyph};
pub use cache::GlyphCache;
pub use fonts::{
    DEFAULT_FAMILY_CHAIN, DEFAULT_TEXT_SIZE, FontFace, FontFamily, FontWeight, GlyphProvider,
    ShapedGlyph, SystemFonts, TextMetrics, TextStyle,
};

/// Why a font query, atlas insertion or glyph rasterisation failed.
///
/// Metric lookups never fail: a missing or unparseable face falls back to a
/// documented synthetic advance, so layout cannot panic on an unusual host
/// font set. The fallback is deterministic for a given request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextError {
    /// The platform font database contained no faces at all.
    NoSystemFonts,
    /// An atlas dimension was zero or larger than the supported limit.
    InvalidAtlasSize {
        /// Requested width in pixels.
        width: u32,
        /// Requested height in pixels.
        height: u32,
    },
    /// The atlas has no shelf left for the requested glyph.
    AtlasFull {
        /// Atlas width in pixels.
        width: u32,
        /// Atlas height in pixels.
        height: u32,
    },
    /// A rasterised coverage buffer does not match its declared size.
    RasterSizeMismatch {
        /// Declared bitmap width.
        width: u32,
        /// Declared bitmap height.
        height: u32,
        /// Number of coverage bytes supplied.
        pixels: usize,
    },
}

impl std::fmt::Display for TextError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoSystemFonts => write!(formatter, "the system font database is empty"),
            Self::InvalidAtlasSize { width, height } => {
                write!(formatter, "glyph atlas size {width}x{height} is not usable")
            }
            Self::AtlasFull { width, height } => {
                write!(formatter, "the {width}x{height} glyph atlas is full")
            }
            Self::RasterSizeMismatch {
                width,
                height,
                pixels,
            } => write!(
                formatter,
                "glyph raster {width}x{height} has {pixels} coverage bytes"
            ),
        }
    }
}

impl std::error::Error for TextError {}

#[cfg(test)]
mod tests {
    use super::{FontSizeKey, TextError};

    #[test]
    fn font_sizes_quantise_to_sixteenths() {
        assert_eq!(FontSizeKey::from_px(12.0).to_px(), 12.0);
        assert_eq!(FontSizeKey::from_px(12.03).to_px(), 12.0);
        assert_eq!(FontSizeKey::from_px(12.04).to_px(), 12.0625);
        assert_eq!(FontSizeKey::from_px(-1.0).to_px(), 1.0);
        assert_eq!(FontSizeKey::from_px(f32::NAN).to_px(), 1.0);
    }

    #[test]
    fn atlas_errors_are_descriptive() {
        let error = TextError::AtlasFull {
            width: 128,
            height: 64,
        };
        assert!(error.to_string().contains("128x64"));
    }
}
