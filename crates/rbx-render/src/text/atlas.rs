//! Deterministic shelf packing for a single-channel glyph coverage atlas.
//!
//! Glyphs are inserted in command order. Each insertion continues the current
//! shelf when it fits and otherwise opens a new shelf below it, so a fixed
//! insertion sequence always produces the same rectangle for every glyph. The
//! atlas never evicts; a full atlas returns [`crate::text::TextError::AtlasFull`]
//! and leaves its contents unchanged.

use std::collections::BTreeMap;

use crate::text::{FontFace, TextError};

/// A font size quantised to sixteenths of a pixel.
///
/// Both metric queries and rasterisation use this key, so layout and drawing
/// see the same advance values. The minimum is one pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FontSizeKey(u16);

impl FontSizeKey {
    /// The smallest representable size, one pixel.
    pub const MIN: Self = Self(16);
    /// The largest representable size, 4095.9375 pixels.
    pub const MAX: Self = Self(u16::MAX);

    /// Quantises a pixel size to the nearest sixteenth, clamped to
    /// [`Self::MIN`]..=[`Self::MAX`].
    ///
    /// Non-finite and non-positive sizes become [`Self::MIN`].
    pub fn from_px(size: f32) -> Self {
        if !size.is_finite() || size <= 1.0 {
            return Self::MIN;
        }
        let bits = (size * 16.0).round().clamp(16.0, u16::MAX as f32);
        Self(bits as u16)
    }

    /// The pixel size represented by this key.
    pub fn to_px(self) -> f32 {
        f32::from(self.0) / 16.0
    }
}

impl Default for FontSizeKey {
    fn default() -> Self {
        Self::MIN
    }
}

/// What a cached glyph is keyed by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GlyphKeyKind {
    /// A character resolved through the face's character map.
    Character(char),
    /// A glyph id produced by shaping the run.
    Glyph(u32),
}

/// One cached glyph identity: face, quantised size and character or glyph id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GlyphKey {
    /// The matched font face request.
    pub face: FontFace,
    /// The quantised pixel size.
    pub size: FontSizeKey,
    /// The character or shaped glyph id whose outline is cached.
    pub kind: GlyphKeyKind,
}

impl GlyphKey {
    /// A key for one character.
    pub fn character(face: FontFace, size: FontSizeKey, character: char) -> Self {
        Self {
            face,
            size,
            kind: GlyphKeyKind::Character(character),
        }
    }

    /// A key for one shaped glyph id.
    pub fn glyph(face: FontFace, size: FontSizeKey, glyph_id: u32) -> Self {
        Self {
            face,
            size,
            kind: GlyphKeyKind::Glyph(glyph_id),
        }
    }
}

/// A rasterised glyph as delivered by a [`crate::text::GlyphProvider`].
///
/// `coverage` is row-major, one byte per pixel, and its length must be
/// `width * height`. `left` and `top` place the bitmap's top-left corner
/// relative to the pen at the baseline, with positive Y pointing down.
#[derive(Debug, Clone, PartialEq)]
pub struct RasterGlyph {
    /// Bitmap width in pixels.
    pub width: u32,
    /// Bitmap height in pixels.
    pub height: u32,
    /// Horizontal offset from the pen position.
    pub left: i32,
    /// Vertical offset from the baseline.
    pub top: i32,
    /// Horizontal advance in pixels.
    pub advance: f32,
    /// Row-major coverage in `0..=255`.
    pub coverage: Vec<u8>,
}

/// A placed glyph in the atlas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AtlasEntry {
    /// Normalised texture coordinates `[min_u, min_v, max_u, max_v]`.
    pub uv: [f32; 4],
    /// Bitmap size in pixels.
    pub size: [f32; 2],
    /// Offset from the pen baseline to the bitmap's top-left corner.
    pub offset: [f32; 2],
    /// Horizontal advance in pixels.
    pub advance: f32,
}

/// One open shelf in the packer.
#[derive(Debug, Clone, Copy)]
struct Shelf {
    y: u32,
    height: u32,
    x: u32,
}

/// A fixed-size RGBA8 glyph atlas.
///
/// RGB channels are white and the alpha channel holds coverage, so the same
/// texture works with a coverage-only text shader. Glyph rectangles are
/// separated by `padding` pixels to keep linear filtering away from
/// neighbouring glyphs.
#[derive(Debug)]
pub struct GlyphAtlas {
    width: u32,
    height: u32,
    padding: u32,
    pixels: Vec<u8>,
    entries: BTreeMap<GlyphKey, AtlasEntry>,
    shelves: Vec<Shelf>,
    generation: u64,
}

impl GlyphAtlas {
    /// The largest supported atlas edge.
    pub const MAX_EDGE: u32 = 16_384;

    /// Creates an empty atlas.
    ///
    /// `padding` is the number of transparent pixels kept around every glyph.
    pub fn new(width: u32, height: u32, padding: u32) -> Result<Self, TextError> {
        if width == 0
            || height == 0
            || width > Self::MAX_EDGE
            || height > Self::MAX_EDGE
            || padding >= width
            || padding >= height
        {
            return Err(TextError::InvalidAtlasSize { width, height });
        }
        let length = (width as usize) * (height as usize) * 4;
        let mut pixels = vec![255_u8; length];
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 0;
        }
        Ok(Self {
            width,
            height,
            padding,
            pixels,
            entries: BTreeMap::new(),
            shelves: Vec::new(),
            generation: 0,
        })
    }

    /// Atlas width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Atlas height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The transparent gap kept around each glyph, in pixels.
    pub fn padding(&self) -> u32 {
        self.padding
    }

    /// The tightly packed RGBA8 pixels uploaded to the GPU.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// A monotonically increasing counter bumped by every content change.
    ///
    /// A renderer can compare it against the generation it last uploaded.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The placement of a cached glyph.
    pub fn entry(&self, key: &GlyphKey) -> Option<AtlasEntry> {
        self.entries.get(key).copied()
    }

    /// The number of cached glyphs, including zero-area glyphs.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no glyph has been inserted.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Empties the atlas, keeping its dimensions and padding.
    pub fn clear(&mut self) {
        for pixel in self.pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 0;
        }
        self.entries.clear();
        self.shelves.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    /// Places `raster` under `key` and returns its atlas entry.
    ///
    /// Inserting an existing key returns the stored entry without copying.
    /// A zero-area raster is cached with zero size and does not touch the
    /// texture. A full atlas returns [`TextError::AtlasFull`] and leaves the
    /// atlas unchanged.
    pub fn insert(&mut self, key: GlyphKey, raster: &RasterGlyph) -> Result<AtlasEntry, TextError> {
        if let Some(entry) = self.entries.get(&key) {
            return Ok(*entry);
        }
        let expected = (raster.width as usize) * (raster.height as usize);
        if raster.coverage.len() != expected {
            return Err(TextError::RasterSizeMismatch {
                width: raster.width,
                height: raster.height,
                pixels: raster.coverage.len(),
            });
        }
        if raster.width == 0 || raster.height == 0 {
            let entry = AtlasEntry {
                uv: [0.0; 4],
                size: [0.0, 0.0],
                offset: [raster.left as f32, raster.top as f32],
                advance: raster.advance,
            };
            self.entries.insert(key, entry);
            self.generation = self.generation.wrapping_add(1);
            return Ok(entry);
        }
        let (x, y) = self.allocate(raster.width, raster.height)?;
        for row in 0..raster.height as usize {
            let source = &raster.coverage[row * raster.width as usize..][..raster.width as usize];
            let start = ((y as usize + row) * self.width as usize + x as usize) * 4;
            for (column, coverage) in source.iter().enumerate() {
                self.pixels[start + column * 4 + 3] = *coverage;
            }
        }
        let entry = AtlasEntry {
            uv: [
                x as f32 / self.width as f32,
                y as f32 / self.height as f32,
                (x + raster.width) as f32 / self.width as f32,
                (y + raster.height) as f32 / self.height as f32,
            ],
            size: [raster.width as f32, raster.height as f32],
            offset: [raster.left as f32, raster.top as f32],
            advance: raster.advance,
        };
        self.entries.insert(key, entry);
        self.generation = self.generation.wrapping_add(1);
        Ok(entry)
    }

    /// Reserves a rectangle, continuing the open shelf or opening a new one.
    fn allocate(&mut self, width: u32, height: u32) -> Result<(u32, u32), TextError> {
        let padding = self.padding;
        let Some(shelf) = self.shelves.last_mut() else {
            if padding + width + padding <= self.width && padding + height + padding <= self.height
            {
                self.shelves.push(Shelf {
                    y: padding,
                    height,
                    x: padding + width + padding,
                });
                return Ok((padding, padding));
            }
            return Err(TextError::AtlasFull {
                width: self.width,
                height: self.height,
            });
        };
        if shelf.x + width + padding <= self.width && shelf.y + height + padding <= self.height {
            let placed = (shelf.x, shelf.y);
            shelf.x += width + padding;
            shelf.height = shelf.height.max(height);
            return Ok(placed);
        }
        let next_y = shelf.y + shelf.height + padding;
        if next_y + height + padding <= self.height {
            *shelf = Shelf {
                y: next_y,
                height,
                x: padding + width + padding,
            };
            return Ok((padding, next_y));
        }
        Err(TextError::AtlasFull {
            width: self.width,
            height: self.height,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{FontSizeKey, GlyphAtlas, GlyphKey, RasterGlyph};
    use crate::text::{FontFace, FontFamily, TextError};

    fn key(character: char, size: u16) -> GlyphKey {
        GlyphKey::character(
            FontFace {
                family: FontFamily::Default,
                weight: crate::text::FontWeight::REGULAR,
                italic: false,
            },
            FontSizeKey::from_px(f32::from(size)),
            character,
        )
    }

    fn raster(width: u32, height: u32, advance: f32, shade: u8) -> RasterGlyph {
        RasterGlyph {
            width,
            height,
            left: 0,
            top: -(height as i32),
            advance,
            coverage: vec![shade; (width * height) as usize],
        }
    }

    #[test]
    fn shelf_packing_is_deterministic() {
        let mut first = GlyphAtlas::new(32, 32, 1).expect("atlas is valid");
        let mut second = GlyphAtlas::new(32, 32, 1).expect("atlas is valid");
        for (character, glyph) in [
            ('A', raster(4, 6, 5.0, 255)),
            ('B', raster(5, 7, 6.0, 200)),
            ('C', raster(3, 4, 4.0, 128)),
        ] {
            let left = first
                .insert(key(character, 12), &glyph)
                .expect("glyph fits");
            let right = second
                .insert(key(character, 12), &glyph)
                .expect("glyph fits");
            assert_eq!(left, right);
        }
        let a = first.entry(&key('A', 12)).expect("A is cached");
        assert_eq!(a.uv, [1.0 / 32.0, 1.0 / 32.0, 5.0 / 32.0, 7.0 / 32.0]);
        let b = first.entry(&key('B', 12)).expect("B is cached");
        assert_eq!(b.uv, [6.0 / 32.0, 1.0 / 32.0, 11.0 / 32.0, 8.0 / 32.0]);
        let c = first.entry(&key('C', 12)).expect("C is cached");
        assert_eq!(c.uv, [12.0 / 32.0, 1.0 / 32.0, 15.0 / 32.0, 5.0 / 32.0]);
        assert_eq!(first.generation(), 3);
        assert_eq!(first.pixels().len(), 32 * 32 * 4);
        assert_eq!(first.pixels()[(32 + 1) * 4 + 3], 255);
    }

    #[test]
    fn repeated_insert_returns_the_same_entry() {
        let mut atlas = GlyphAtlas::new(32, 32, 1).expect("atlas is valid");
        let glyph = raster(4, 4, 5.0, 255);
        let first = atlas.insert(key('A', 12), &glyph).expect("glyph fits");
        let generation = atlas.generation();
        let second = atlas.insert(key('A', 12), &glyph).expect("glyph fits");
        assert_eq!(first, second);
        assert_eq!(atlas.generation(), generation);
        assert_eq!(atlas.len(), 1);
    }

    #[test]
    fn full_atlas_keeps_its_contents() {
        let mut atlas = GlyphAtlas::new(5, 5, 1).expect("atlas is valid");
        let generation = atlas.generation();
        let error = atlas
            .insert(key('A', 12), &raster(4, 4, 5.0, 255))
            .expect_err("padding leaves no room");
        assert_eq!(
            error,
            TextError::AtlasFull {
                width: 5,
                height: 5
            }
        );
        assert_eq!(atlas.generation(), generation);
        assert!(atlas.is_empty());
    }

    #[test]
    fn zero_area_glyphs_are_cached_without_pixels() {
        let mut atlas = GlyphAtlas::new(8, 8, 1).expect("atlas is valid");
        let entry = atlas
            .insert(key(' ', 12), &raster(0, 0, 3.0, 0))
            .expect("zero area fits");
        assert_eq!(entry.size, [0.0, 0.0]);
        assert_eq!(entry.advance, 3.0);
        assert!(atlas.entry(&key(' ', 12)).is_some());
    }
}
