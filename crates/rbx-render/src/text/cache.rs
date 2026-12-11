//! The glyph cache that ties a [`GlyphProvider`] to a packed atlas.
//!
//! Metrics and rasterisation share one quantised size key, so the advance the
//! layout pass measured matches the advance the overlay uses to place glyphs.

use std::collections::BTreeMap;

use crate::text::atlas::{AtlasEntry, FontSizeKey, GlyphAtlas, GlyphKey, RasterGlyph};
use crate::text::{FontFace, GlyphProvider, ShapedGlyph, SystemFonts, TextError, TextStyle};

/// The largest number of shaped runs kept by one cache.
const SHAPE_CACHE_LIMIT: usize = 512;

/// A bounded glyph rasterisation cache.
///
/// The atlas never evicts. A full atlas is reported as
/// [`TextError::AtlasFull`]; a caller that needs more room clears the cache
/// with [`GlyphCache::clear`] (which also advances the atlas generation so the
/// renderer re-uploads it).
#[derive(Debug)]
pub struct GlyphCache {
    provider: Box<dyn GlyphProvider>,
    atlas: GlyphAtlas,
    entries: BTreeMap<GlyphKey, Option<AtlasEntry>>,
    shapes: BTreeMap<(FontFace, FontSizeKey, String), Option<Vec<ShapedGlyph>>>,
}

impl GlyphCache {
    /// Creates a cache over `provider` and `atlas`.
    pub fn new(provider: Box<dyn GlyphProvider>, atlas: GlyphAtlas) -> Self {
        Self {
            provider,
            atlas,
            entries: BTreeMap::new(),
            shapes: BTreeMap::new(),
        }
    }

    /// Creates a cache backed by the platform font set.
    pub fn system(atlas: GlyphAtlas) -> Result<Self, TextError> {
        Ok(Self::new(Box::new(SystemFonts::new()?), atlas))
    }

    /// The provider used for metric and rasterisation queries.
    pub fn provider(&self) -> &dyn GlyphProvider {
        self.provider.as_ref()
    }

    /// The atlas the cache fills.
    pub fn atlas(&self) -> &GlyphAtlas {
        &self.atlas
    }

    /// The atlas texture generation last seen; see [`GlyphAtlas::generation`].
    pub fn generation(&self) -> u64 {
        self.atlas.generation()
    }

    /// Ensures the glyph is in the atlas and returns its placement.
    ///
    /// `Ok(None)` means the character has no drawable outline. The negative
    /// result is cached so a missing glyph is rasterised once.
    pub fn glyph(
        &mut self,
        face: &FontFace,
        size: FontSizeKey,
        character: char,
    ) -> Result<Option<AtlasEntry>, TextError> {
        let key = GlyphKey::character(face.clone(), size, character);
        if let Some(cached) = self.entries.get(&key) {
            return Ok(*cached);
        }
        let raster: Option<RasterGlyph> = self.provider.rasterize(face, size, character)?;
        let entry = match raster {
            Some(raster) => {
                let entry = self.atlas.insert(key.clone(), &raster)?;
                Some(entry)
            }
            None => None,
        };
        self.entries.insert(key, entry);
        Ok(entry)
    }

    /// Ensures a shaped glyph id is in the atlas and returns its placement.
    ///
    /// The id must come from [`GlyphCache::shape`] with the same face and
    /// size; a provider never substitutes another face's glyph id.
    pub fn glyph_id(
        &mut self,
        face: &FontFace,
        size: FontSizeKey,
        glyph_id: u32,
    ) -> Result<Option<AtlasEntry>, TextError> {
        let key = GlyphKey::glyph(face.clone(), size, glyph_id);
        if let Some(cached) = self.entries.get(&key) {
            return Ok(*cached);
        }
        let raster: Option<RasterGlyph> = self.provider.rasterize_glyph(face, size, glyph_id)?;
        let entry = match raster {
            Some(raster) => {
                let entry = self.atlas.insert(key.clone(), &raster)?;
                Some(entry)
            }
            None => None,
        };
        self.entries.insert(key, entry);
        Ok(entry)
    }

    /// The shaped glyph sequence of a run, cached by face, size and text.
    ///
    /// `None` means the provider does not shape runs; callers then place one
    /// character at a time. Results are cached because the overlay asks for
    /// the same runs every frame.
    pub fn shape(
        &mut self,
        face: &FontFace,
        size: FontSizeKey,
        text: &str,
    ) -> Option<Vec<ShapedGlyph>> {
        let key = (face.clone(), size, text.to_owned());
        if let Some(cached) = self.shapes.get(&key) {
            return cached.clone();
        }
        let shaped = self.provider.shape(face, size, text);
        if self.shapes.len() >= SHAPE_CACHE_LIMIT {
            self.shapes.clear();
        }
        self.shapes.insert(key, shaped.clone());
        shaped
    }

    /// The advance of one character, using the provider's quantised size.
    pub fn advance_char(&self, character: char, face: &FontFace, size: FontSizeKey) -> f32 {
        self.provider.advance_char(character, face, size)
    }

    /// The summed advance of a grapheme cluster.
    pub fn advance(&self, cluster: &str, style: &TextStyle) -> f32 {
        self.provider
            .advance(cluster, &style.font, style.size_key())
    }

    /// The ascent of a style in pixels.
    pub fn ascent(&self, style: &TextStyle) -> f32 {
        self.provider.ascent(&style.font, style.size_key())
    }

    /// The descent of a style in pixels, negative below the baseline.
    pub fn descent(&self, style: &TextStyle) -> f32 {
        self.provider.descent(&style.font, style.size_key())
    }

    /// The provider's recommended line gap.
    pub fn line_gap(&self, style: &TextStyle) -> f32 {
        self.provider.line_gap(&style.font, style.size_key())
    }

    /// Drops every cached glyph and clears the atlas.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.shapes.clear();
        self.atlas.clear();
    }

    /// The number of cached glyph queries, including missing glyphs.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing has been queried yet.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::GlyphCache;
    use crate::text::{
        FontFace, FontFamily, FontSizeKey, FontWeight, GlyphAtlas, GlyphProvider, RasterGlyph,
        TextError, TextStyle,
    };

    #[derive(Debug)]
    struct Synthetic;

    impl GlyphProvider for Synthetic {
        fn advance_char(&self, character: char, _face: &FontFace, size: FontSizeKey) -> f32 {
            let scale = size.to_px();
            match character {
                'i' => scale * 0.25,
                'W' => scale,
                _ => scale * 0.5,
            }
        }

        fn ascent(&self, _face: &FontFace, size: FontSizeKey) -> f32 {
            size.to_px() * 0.8
        }

        fn rasterize(
            &self,
            face: &FontFace,
            size: FontSizeKey,
            character: char,
        ) -> Result<Option<RasterGlyph>, TextError> {
            if character == ' ' {
                return Ok(None);
            }
            let width = 3;
            let height = 4;
            Ok(Some(RasterGlyph {
                width,
                height,
                left: 0,
                top: -(height as i32),
                advance: self.advance_char(character, face, size),
                coverage: vec![200; (width * height) as usize],
            }))
        }
    }

    fn cache(width: u32, height: u32) -> GlyphCache {
        GlyphCache::new(
            Box::new(Synthetic),
            GlyphAtlas::new(width, height, 1).expect("atlas is valid"),
        )
    }

    fn face() -> FontFace {
        FontFace {
            family: FontFamily::Named("Synthetic".to_owned()),
            weight: FontWeight::REGULAR,
            italic: false,
        }
    }

    #[test]
    fn synthetic_glyphs_pack_deterministically() {
        let mut first = cache(32, 32);
        let mut second = cache(32, 32);
        let size = FontSizeKey::from_px(12.0);
        for character in ['A', 'B', 'C'] {
            let left = first
                .glyph(&face(), size, character)
                .expect("atlas has room");
            let right = second
                .glyph(&face(), size, character)
                .expect("atlas has room");
            assert_eq!(left, right);
        }
        assert_eq!(first.atlas().generation(), second.atlas().generation());
        assert_eq!(
            first.atlas().pixels(),
            second.atlas().pixels(),
            "identical insertion order produces identical pixels"
        );
        let entry = first
            .glyph(&face(), size, 'A')
            .expect("atlas has room")
            .expect("A has an outline");
        assert_eq!(entry.uv, [1.0 / 32.0, 1.0 / 32.0, 4.0 / 32.0, 5.0 / 32.0]);
    }

    #[test]
    fn missing_glyphs_advance_but_do_not_allocate() {
        let mut cache = cache(32, 32);
        let size = FontSizeKey::from_px(10.0);
        assert_eq!(cache.glyph(&face(), size, ' ').expect("no error"), None);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.atlas().generation(), 0);
        assert_eq!(
            cache.advance(
                "A i",
                &TextStyle {
                    font: face(),
                    size: Some(10.0),
                }
            ),
            12.5
        );
    }

    #[test]
    fn clear_resets_the_atlas_generation() {
        let mut cache = cache(32, 32);
        let size = FontSizeKey::from_px(12.0);
        cache.glyph(&face(), size, 'A').expect("atlas has room");
        let before = cache.generation();
        cache.clear();
        assert!(cache.is_empty());
        assert!(cache.atlas().generation() > before);
        let entry = cache.glyph(&face(), size, 'A').expect("atlas has room");
        assert!(entry.is_some());
    }
}
