//! System font discovery, family matching and glyph rasterisation.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use fontdb::Database;

use crate::text::{FontSizeKey, RasterGlyph, TextError};

/// The pixel size used when a text style has no explicit size.
pub const DEFAULT_TEXT_SIZE: f32 = 14.0;

/// Families tried, in order, when an object asks for the engine default
/// family or names a family the platform does not provide.
///
/// The list starts with the family the public UI documentation describes as
/// the engine default and continues with families shipped by common Linux,
/// Windows and macOS installations. It is a preference order: the first
/// installed family wins, and when none is present the matcher falls back to
/// any installed face.
pub const DEFAULT_FAMILY_CHAIN: &[&str] = &[
    "Roboto",
    "Arial",
    "Helvetica Neue",
    "Helvetica",
    "Liberation Sans",
    "DejaVu Sans",
    "Noto Sans",
    "Segoe UI",
    "Ubuntu",
    "Cantarell",
    "FreeSans",
    "Nimbus Sans",
    "sans-serif",
];

/// A CSS-like font weight, in hundreds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
}

impl Default for FontWeight {
    fn default() -> Self {
        Self::REGULAR
    }
}

/// A requested font family.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum FontFamily {
    /// The engine's default UI family; resolved through
    /// [`DEFAULT_FAMILY_CHAIN`].
    #[default]
    Default,
    /// A family name from the platform font set. Commas separate
    /// alternatives.
    Named(String),
}

/// A font family, weight and italic style.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct FontFace {
    /// The family.
    pub family: FontFamily,
    /// The weight.
    pub weight: FontWeight,
    /// Whether an italic face is requested.
    pub italic: bool,
}

impl FontFace {
    /// Builds a regular face in the default family.
    pub fn new() -> Self {
        Self::default()
    }
}

/// The metrics style passed to a [`GlyphProvider`].
///
/// The shape matches the fields `rbx-gui` uses for measurement: a face and an
/// optional pixel size. A missing size means [`DEFAULT_TEXT_SIZE`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TextStyle {
    /// The requested face.
    pub font: FontFace,
    /// A run-specific pixel size, or `None` for the default.
    pub size: Option<f32>,
}

impl TextStyle {
    /// Builds a style with no size override.
    pub fn new(font: FontFace) -> Self {
        Self { font, size: None }
    }

    /// The effective size, using `base` only when the style has no value.
    pub fn size_or(&self, base: f32) -> f32 {
        self.size.unwrap_or(base)
    }

    /// The quantised rasterisation size.
    pub fn size_key(&self) -> FontSizeKey {
        FontSizeKey::from_px(self.size_or(DEFAULT_TEXT_SIZE))
    }
}

/// One glyph of a shaped run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShapedGlyph {
    /// The font's glyph index after GSUB substitution.
    pub glyph_id: u32,
    /// Horizontal advance in pixels at the requested size.
    pub advance: f32,
    /// Horizontal placement offset in pixels.
    pub x_offset: f32,
    /// Vertical placement offset in pixels, positive downward.
    pub y_offset: f32,
    /// Byte offset of the cluster the glyph came from.
    pub cluster: u32,
}

/// A source of glyph metrics and rasterised coverage.
///
/// The trait exists so tests and tools can supply a deterministic synthetic
/// font without committing any font file. All methods take `&self`; a
/// provider that parses fonts lazily caches them internally.
pub trait GlyphProvider: std::fmt::Debug {
    /// The horizontal advance of one character in pixels.
    fn advance_char(&self, character: char, face: &FontFace, size: FontSizeKey) -> f32;

    /// The summed advance of every character in a grapheme cluster.
    ///
    /// The default implementation sums [`GlyphProvider::advance_char`], which
    /// is the contract `rbx-gui`'s layout observes through the adapter.
    fn advance(&self, cluster: &str, face: &FontFace, size: FontSizeKey) -> f32 {
        cluster
            .chars()
            .map(|character| self.advance_char(character, face, size))
            .sum()
    }

    /// The ascent above the baseline in pixels.
    fn ascent(&self, face: &FontFace, size: FontSizeKey) -> f32;

    /// The descent below the baseline, negative in pixels.
    fn descent(&self, face: &FontFace, size: FontSizeKey) -> f32 {
        -0.25 * self.ascent(face, size)
    }

    /// The recommended extra line gap in pixels.
    fn line_gap(&self, _face: &FontFace, _size: FontSizeKey) -> f32 {
        0.0
    }

    /// Rasterises one glyph.
    ///
    /// `Ok(None)` means the character has no drawable outline (for example a
    /// space) or no glyph in the resolved face; layout still advances by the
    /// value from [`GlyphProvider::advance_char`].
    fn rasterize(
        &self,
        face: &FontFace,
        size: FontSizeKey,
        character: char,
    ) -> Result<Option<RasterGlyph>, TextError>;

    /// Shapes a run, returning the substituted glyph sequence.
    ///
    /// `None` means this provider has no run shaping; the renderer then
    /// places the run one character at a time. A provider that shapes must
    /// return the same advances the layout measured with, so ligature text
    /// such as an icon name becomes one glyph and its advance.
    fn shape(&self, _face: &FontFace, _size: FontSizeKey, _text: &str) -> Option<Vec<ShapedGlyph>> {
        None
    }

    /// Rasterises one glyph id produced by [`GlyphProvider::shape`].
    ///
    /// `Ok(None)` when the shaping face has no outline for the id. The glyph
    /// id is face-local; a provider must not substitute a glyph id from a
    /// different face.
    fn rasterize_glyph(
        &self,
        _face: &FontFace,
        _size: FontSizeKey,
        _glyph_id: u32,
    ) -> Result<Option<RasterGlyph>, TextError> {
        Ok(None)
    }
}

impl<T: GlyphProvider + ?Sized> GlyphProvider for Arc<T> {
    fn advance_char(&self, character: char, face: &FontFace, size: FontSizeKey) -> f32 {
        (**self).advance_char(character, face, size)
    }

    fn advance(&self, cluster: &str, face: &FontFace, size: FontSizeKey) -> f32 {
        (**self).advance(cluster, face, size)
    }

    fn ascent(&self, face: &FontFace, size: FontSizeKey) -> f32 {
        (**self).ascent(face, size)
    }

    fn descent(&self, face: &FontFace, size: FontSizeKey) -> f32 {
        (**self).descent(face, size)
    }

    fn line_gap(&self, face: &FontFace, size: FontSizeKey) -> f32 {
        (**self).line_gap(face, size)
    }

    fn rasterize(
        &self,
        face: &FontFace,
        size: FontSizeKey,
        character: char,
    ) -> Result<Option<RasterGlyph>, TextError> {
        (**self).rasterize(face, size, character)
    }

    fn shape(&self, face: &FontFace, size: FontSizeKey, text: &str) -> Option<Vec<ShapedGlyph>> {
        (**self).shape(face, size, text)
    }

    fn rasterize_glyph(
        &self,
        face: &FontFace,
        size: FontSizeKey,
        glyph_id: u32,
    ) -> Result<Option<RasterGlyph>, TextError> {
        (**self).rasterize_glyph(face, size, glyph_id)
    }
}

/// One face in the loaded platform set.
#[derive(Debug)]
struct FaceData {
    id: fontdb::ID,
    families: Vec<String>,
    weight: u16,
    italic: bool,
    font: OnceLock<Option<FontVec>>,
}

/// The platform font set plus the family-matching rules.
///
/// Construction copies only font metadata. Font outlines are read from
/// `fontdb` and parsed on first use, so an installation with hundreds of
/// fonts does not pay for outlines it never draws.
#[derive(Debug)]
pub struct SystemFonts {
    database: Database,
    faces: Vec<FaceData>,
    selection: Mutex<HashMap<FontFace, Option<usize>>>,
}

impl SystemFonts {
    /// Loads every font the platform advertises through `fontdb`.
    ///
    /// Fails with [`TextError::NoSystemFonts`] when the database is empty.
    pub fn new() -> Result<Self, TextError> {
        let mut database = Database::new();
        database.load_system_fonts();
        Self::from_database(database)
    }

    /// Builds the matcher over an already configured database.
    ///
    /// A request is resolved in this order:
    ///
    /// 1. the requested family name, case-insensitively, when it is
    ///    [`FontFamily::Named`]; commas separate alternatives;
    /// 2. each entry of [`DEFAULT_FAMILY_CHAIN`] in order (a `Default`
    ///    request starts here);
    /// 3. any installed face.
    ///
    /// Within one family, faces are ranked by italic style first (an exact
    /// match wins; an upright face is used when no italic exists and the
    /// reverse is avoided when italic was not requested), then by absolute
    /// weight distance, preferring the heavier face on a tie, then by
    /// database order. Unknown names therefore never fail.
    pub fn from_database(database: Database) -> Result<Self, TextError> {
        let faces: Vec<FaceData> = database
            .faces()
            .map(|info| FaceData {
                id: info.id,
                families: info
                    .families
                    .iter()
                    .map(|(family, _)| family.clone())
                    .collect(),
                weight: info.weight.0,
                italic: info.style != fontdb::Style::Normal,
                font: OnceLock::new(),
            })
            .collect();
        if faces.is_empty() {
            return Err(TextError::NoSystemFonts);
        }
        Ok(Self {
            database,
            faces,
            selection: Mutex::new(HashMap::new()),
        })
    }

    /// The number of installed faces.
    pub fn face_count(&self) -> usize {
        self.faces.len()
    }

    /// The metrics method shape `rbx-gui`'s `FontMetrics` adapter calls.
    pub fn advance(&self, cluster: &str, style: &TextStyle) -> f32 {
        GlyphProvider::advance(self, cluster, &style.font, style.size_key())
    }

    /// The ascent of `style`'s resolved face in pixels.
    pub fn ascent(&self, style: &TextStyle) -> f32 {
        GlyphProvider::ascent(self, &style.font, style.size_key())
    }

    /// The line height of `style`: ascent minus descent plus line gap.
    pub fn line_height(&self, style: &TextStyle) -> f32 {
        let size = style.size_key();
        GlyphProvider::ascent(self, &style.font, size)
            - GlyphProvider::descent(self, &style.font, size)
            + GlyphProvider::line_gap(self, &style.font, size)
    }

    /// The index of the face a request resolves to, if any face parses.
    fn resolve(&self, face: &FontFace) -> Option<usize> {
        {
            let cache = self
                .selection
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(cached) = cache.get(face) {
                return *cached;
            }
        }
        let mut selected =
            select_index(&self.faces, face).filter(|index| self.font(*index).is_some());
        if selected.is_none() {
            selected = (0..self.faces.len()).find(|index| self.font(*index).is_some());
        }
        let mut cache = self
            .selection
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.insert(face.clone(), selected);
        selected
    }

    /// Parses and caches the outline data for one face.
    fn font(&self, index: usize) -> Option<&FontVec> {
        let face = self.faces.get(index)?;
        face.font
            .get_or_init(|| {
                self.database
                    .with_face_data(face.id, |bytes, face_index| {
                        FontVec::try_from_vec_and_index(bytes.to_vec(), face_index).ok()
                    })
                    .flatten()
            })
            .as_ref()
    }

    fn scaled(
        &self,
        face: &FontFace,
        size: FontSizeKey,
    ) -> Option<ab_glyph::PxScaleFont<&FontVec>> {
        let index = self.resolve(face)?;
        let font = self.font(index)?;
        Some(font.as_scaled(PxScale::from(size.to_px())))
    }
}

impl GlyphProvider for SystemFonts {
    fn advance_char(&self, character: char, face: &FontFace, size: FontSizeKey) -> f32 {
        let Some(scaled) = self.scaled(face, size) else {
            return size.to_px() * 0.5;
        };
        scaled.h_advance(scaled.glyph_id(character))
    }

    fn ascent(&self, face: &FontFace, size: FontSizeKey) -> f32 {
        let Some(scaled) = self.scaled(face, size) else {
            return size.to_px() * 0.8;
        };
        scaled.ascent()
    }

    fn descent(&self, face: &FontFace, size: FontSizeKey) -> f32 {
        let Some(scaled) = self.scaled(face, size) else {
            return -size.to_px() * 0.2;
        };
        scaled.descent()
    }

    fn line_gap(&self, face: &FontFace, size: FontSizeKey) -> f32 {
        let Some(scaled) = self.scaled(face, size) else {
            return 0.0;
        };
        scaled.line_gap()
    }

    fn rasterize(
        &self,
        face: &FontFace,
        size: FontSizeKey,
        character: char,
    ) -> Result<Option<RasterGlyph>, TextError> {
        let Some(scaled) = self.scaled(face, size) else {
            return Ok(None);
        };
        let glyph = scaled.scaled_glyph(character);
        let advance = scaled.h_advance(glyph.id);
        let Some(outlined) = scaled.outline_glyph(glyph) else {
            return Ok(None);
        };
        let bounds = outlined.px_bounds();
        let width = bounds.width().max(0.0) as u32;
        let height = bounds.height().max(0.0) as u32;
        if width == 0 || height == 0 {
            return Ok(None);
        }
        let mut coverage = vec![0_u8; (width as usize) * (height as usize)];
        outlined.draw(|x, y, value| {
            if x < width && y < height {
                let clamped = value.clamp(0.0, 1.0);
                coverage[(y as usize) * (width as usize) + (x as usize)] =
                    (clamped * 255.0).round() as u8;
            }
        });
        Ok(Some(RasterGlyph {
            width,
            height,
            left: bounds.min.x as i32,
            top: bounds.min.y as i32,
            advance,
            coverage,
        }))
    }
}

/// The metrics adapter the integration layer wraps in `rbx-gui`'s
/// `FontMetrics` implementation.
#[derive(Debug, Clone)]
pub struct TextMetrics {
    fonts: Arc<SystemFonts>,
}

impl TextMetrics {
    /// Loads the platform font set.
    pub fn new() -> Result<Self, TextError> {
        Ok(Self {
            fonts: Arc::new(SystemFonts::new()?),
        })
    }

    /// Shares an already loaded font set.
    pub fn from_fonts(fonts: Arc<SystemFonts>) -> Self {
        Self { fonts }
    }

    /// The shared font set, for a [`crate::text::GlyphCache`] that should not
    /// load the database twice.
    pub fn fonts(&self) -> &Arc<SystemFonts> {
        &self.fonts
    }

    /// The advance width of one shaped grapheme cluster.
    ///
    /// This is the method the `rbx-gui` adapter forwards to; its signature
    /// matches the trait shape `advance(cluster, style)`.
    pub fn advance(&self, cluster: &str, style: &TextStyle) -> f32 {
        GlyphProvider::advance(&*self.fonts, cluster, &style.font, style.size_key())
    }

    /// The ascent of `style` in pixels.
    pub fn ascent(&self, style: &TextStyle) -> f32 {
        GlyphProvider::ascent(&*self.fonts, &style.font, style.size_key())
    }

    /// The line height of `style` in pixels.
    pub fn line_height(&self, style: &TextStyle) -> f32 {
        GlyphProvider::ascent(&*self.fonts, &style.font, style.size_key())
            - GlyphProvider::descent(&*self.fonts, &style.font, style.size_key())
            + GlyphProvider::line_gap(&*self.fonts, &style.font, style.size_key())
    }
}

fn family_names(family: &FontFamily) -> Vec<&str> {
    match family {
        FontFamily::Default => DEFAULT_FAMILY_CHAIN.to_vec(),
        FontFamily::Named(name) => {
            let mut names: Vec<&str> = name
                .split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .collect();
            if names.is_empty() {
                names = DEFAULT_FAMILY_CHAIN.to_vec();
            } else {
                names.extend_from_slice(DEFAULT_FAMILY_CHAIN);
            }
            names
        }
    }
}

fn style_distance(face_italic: bool, requested_italic: bool) -> u8 {
    u8::from(face_italic != requested_italic)
}

fn best_in_family(faces: &[FaceData], name: &str, request: &FontFace) -> Option<usize> {
    faces
        .iter()
        .enumerate()
        .filter(|(_, face)| {
            face.families
                .iter()
                .any(|family| family.eq_ignore_ascii_case(name))
        })
        .min_by_key(|(index, face)| {
            (
                style_distance(face.italic, request.italic),
                u16::abs_diff(face.weight, request.weight.0),
                std::cmp::Reverse(face.weight),
                *index,
            )
        })
        .map(|(index, _)| index)
}

fn best_overall(faces: &[FaceData], request: &FontFace) -> Option<usize> {
    faces
        .iter()
        .enumerate()
        .min_by_key(|(index, face)| {
            (
                style_distance(face.italic, request.italic),
                u16::abs_diff(face.weight, request.weight.0),
                std::cmp::Reverse(face.weight),
                *index,
            )
        })
        .map(|(index, _)| index)
}

fn select_index(faces: &[FaceData], request: &FontFace) -> Option<usize> {
    for name in family_names(&request.family) {
        if let Some(index) = best_in_family(faces, name, request) {
            return Some(index);
        }
    }
    best_overall(faces, request)
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_FAMILY_CHAIN, FaceData, FontFace, FontFamily, FontWeight, select_index};

    fn face(families: &[&str], weight: u16, italic: bool) -> FaceData {
        FaceData {
            id: fontdb::ID::dummy(),
            families: families.iter().map(|family| (*family).to_owned()).collect(),
            weight,
            italic,
            font: std::sync::OnceLock::new(),
        }
    }

    #[test]
    fn exact_family_and_weight_win() {
        let faces = vec![
            face(&["DejaVu Sans"], 400, false),
            face(&["Some UI Font"], 700, false),
        ];
        let request = FontFace {
            family: FontFamily::Named("Some UI Font".to_owned()),
            weight: FontWeight::BOLD,
            italic: false,
        };
        assert_eq!(select_index(&faces, &request), Some(1));
    }

    #[test]
    fn weight_ties_prefer_the_heavier_face() {
        let faces = vec![face(&["Custom"], 300, false), face(&["Custom"], 500, false)];
        let request = FontFace {
            family: FontFamily::Named("Custom".to_owned()),
            weight: FontWeight::REGULAR,
            italic: false,
        };
        assert_eq!(select_index(&faces, &request), Some(1));
    }

    #[test]
    fn italic_falls_back_to_upright() {
        let faces = vec![face(&["Custom"], 400, false), face(&["Custom"], 700, false)];
        let request = FontFace {
            family: FontFamily::Named("Custom".to_owned()),
            weight: FontWeight::REGULAR,
            italic: true,
        };
        assert_eq!(select_index(&faces, &request), Some(0));
    }

    #[test]
    fn unknown_family_uses_the_default_chain() {
        let faces = vec![
            face(&["DejaVu Sans"], 400, false),
            face(&["Comic Relief"], 400, false),
        ];
        let request = FontFace {
            family: FontFamily::Named("Not Installed".to_owned()),
            weight: FontWeight::REGULAR,
            italic: false,
        };
        assert_eq!(select_index(&faces, &request), Some(0));
        assert!(DEFAULT_FAMILY_CHAIN.contains(&"DejaVu Sans"));
    }

    #[test]
    fn any_face_is_the_last_resort() {
        let faces = vec![face(&["Unlisted"], 400, false)];
        let request = FontFace::default();
        assert_eq!(select_index(&faces, &request), Some(0));
    }

    #[test]
    fn named_lists_try_alternatives_in_order() {
        let faces = vec![face(&["Second"], 400, false)];
        let request = FontFace {
            family: FontFamily::Named("Missing, Second".to_owned()),
            weight: FontWeight::REGULAR,
            italic: false,
        };
        assert_eq!(select_index(&faces, &request), Some(0));
    }
}
