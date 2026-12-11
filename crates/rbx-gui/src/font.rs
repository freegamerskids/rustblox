//! Font families, face selection, shaping and glyph rasterisation.
//!
//! The engine ships no font files. A [`FontSource`] supplies the family JSON
//! descriptors and the TTF/OTF face bytes that `rbxasset://fonts/...` names;
//! [`FontRegistry`] parses them, picks the face that matches a weight and
//! italic request, applies the documented fallback chain and measures or
//! rasterises glyphs with `ab_glyph`.
//!
//! Runs that one face can cover completely are shaped with `rustybuzz`, which
//! applies the font's OpenType GSUB ligatures (`liga`/`rlig`) and kerning.
//! [`FontRegistry::shape`] returns the glyph sequence and advances the layout
//! measures with, and [`FontRegistry::rasterize_glyph`] draws those glyph ids,
//! so ligature text such as the Builder Icons names measures and renders as
//! the substituted glyph.
//!
//! The registry is renderer-agnostic: [`FontRegistry::advance`] is the metric
//! the layout uses, and [`FontRegistry::rasterize`] is the coverage buffer the
//! glyph cache uploads, so both see the same face data.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;

use ab_glyph::{Font, FontVec, GlyphId, PxScale, ScaleFont};
use rustybuzz::ttf_parser;
use serde::Deserialize;

use crate::enums::{FontFace, FontFamily, FontWeight};

/// The family JSON stem tried first for [`FontFamily::Default`].
pub const DEFAULT_FAMILY_STEM: &str = "BuilderSans";

/// The family stems tried in order for the default UI family.
///
/// The client packages ship Builder Sans as the modern default. The remaining
/// stems keep older places and partially cached installs readable.
pub const DEFAULT_FAMILY_CHAIN: &[&str] = &[
    "BuilderSans",
    "SourceSansPro",
    "LegacyArial",
    "Arimo",
    "Roboto",
];

/// The URI prefix of a family descriptor.
pub const FAMILY_URI_PREFIX: &str = "rbxasset://fonts/families/";

/// The pixel size used when a caller supplies an unusable size.
pub const DEFAULT_FONT_SIZE: f32 = 14.0;

/// The largest face file a source may return.
pub const MAX_FACE_BYTES: usize = 16 << 20;

/// Supplies family descriptors and face bytes to a [`FontRegistry`].
///
/// `read` receives a reference exactly as it appears in the family JSON, for
/// example `rbxasset://fonts/families/BuilderSans.json` or
/// `rbxasset://fonts/BuilderSans-Regular.otf`. A source that cannot resolve a
/// reference returns `None`; the family or face is then unavailable.
pub trait FontSource: fmt::Debug {
    /// Reads the bytes behind one reference.
    fn read(&self, reference: &str) -> Option<Vec<u8>>;

    /// Lists the available family JSON stems.
    ///
    /// The registry uses this only to match a display name such as
    /// `Arimo (Legacy)` or `Builder Sans` to a stem such as `LegacyArial` or
    /// `BuilderSans`. A source may return an empty list.
    fn family_stems(&self) -> Vec<String> {
        Vec::new()
    }
}

/// A failure to parse a family descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontError {
    /// The bytes are not valid JSON or do not match the schema.
    Json(String),
    /// The descriptor has no display name.
    MissingName,
    /// The descriptor has no usable face.
    NoFaces,
}

impl fmt::Display for FontError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(detail) => write!(formatter, "font family JSON: {detail}"),
            Self::MissingName => formatter.write_str("font family JSON has no name"),
            Self::NoFaces => formatter.write_str("font family JSON has no usable face"),
        }
    }
}

impl std::error::Error for FontError {}

/// How a family treats glyphs missing from its own faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontLoadStrategy {
    /// Fall through to the default family chain.
    #[default]
    FamilyFallback,
    /// Use only this family's faces.
    SameFamilyOnly,
}

/// One face declared by a family descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontFaceDef {
    /// The face name, such as `Regular` or `Bold`.
    pub name: String,
    /// The requested weight.
    pub weight: FontWeight,
    /// Whether the face is italic (or oblique).
    pub italic: bool,
    /// The face asset reference.
    pub asset_id: String,
}

/// A parsed family descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontFamilyDef {
    /// The display name, such as `Builder Sans`.
    pub name: String,
    /// The fallback strategy.
    pub load_strategy: FontLoadStrategy,
    /// The declared faces, in document order.
    pub faces: Vec<FontFaceDef>,
}

#[derive(Deserialize)]
struct FamilyJson {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "loadStrategy")]
    load_strategy: Option<String>,
    #[serde(default)]
    faces: Vec<FaceJson>,
}

#[derive(Deserialize)]
struct FaceJson {
    #[serde(default)]
    name: String,
    #[serde(default)]
    weight: Option<u16>,
    #[serde(default)]
    style: Option<String>,
    #[serde(default, rename = "assetId")]
    asset_id: String,
}

impl FontFamilyDef {
    /// Parses a family descriptor.
    ///
    /// Unknown fields are ignored. A face with an empty asset reference, an
    /// unknown style or no alpha-numeric name is skipped; the descriptor must
    /// still name the family and declare at least one usable face.
    pub fn parse(bytes: &[u8]) -> Result<Self, FontError> {
        let json: FamilyJson =
            serde_json::from_slice(bytes).map_err(|error| FontError::Json(error.to_string()))?;
        let name = json.name.trim();
        if name.is_empty() {
            return Err(FontError::MissingName);
        }
        let load_strategy = match json
            .load_strategy
            .as_deref()
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("samefamilyonly") | Some("same_family_only") | Some("same-family-only") => {
                FontLoadStrategy::SameFamilyOnly
            }
            _ => FontLoadStrategy::FamilyFallback,
        };
        let mut faces = Vec::new();
        for face in json.faces {
            let asset_id = face.asset_id.trim();
            if asset_id.is_empty() || !asset_id.contains("://") {
                continue;
            }
            let italic = match face.style.as_deref().map(str::trim) {
                None | Some("") => false,
                Some(style) if style.eq_ignore_ascii_case("normal") => false,
                Some(style)
                    if style.eq_ignore_ascii_case("italic")
                        || style.eq_ignore_ascii_case("oblique") =>
                {
                    true
                }
                Some(_) => continue,
            };
            let weight = face
                .weight
                .filter(|weight| *weight > 0 && *weight <= 1000)
                .map_or(FontWeight::REGULAR, FontWeight);
            let face_name = if face.name.trim().is_empty() {
                format!("{name} {}", weight.0)
            } else {
                face.name.trim().to_owned()
            };
            faces.push(FontFaceDef {
                name: face_name,
                weight,
                italic,
                asset_id: asset_id.to_owned(),
            });
        }
        if faces.is_empty() {
            return Err(FontError::NoFaces);
        }
        Ok(Self {
            name: name.to_owned(),
            load_strategy,
            faces,
        })
    }
}

/// A rasterised glyph's coverage buffer.
#[derive(Debug, Clone, PartialEq)]
pub struct RasterizedGlyph {
    /// Bitmap width in pixels.
    pub width: u32,
    /// Bitmap height in pixels.
    pub height: u32,
    /// Left edge relative to the glyph origin.
    pub left: i32,
    /// Top edge relative to the baseline.
    pub top: i32,
    /// Horizontal advance in pixels.
    pub advance: f32,
    /// Top-down coverage, one byte per pixel.
    pub coverage: Vec<u8>,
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

/// The vertical metrics of one resolved face at one size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontVerticalMetrics {
    /// Distance from the baseline to the top of the line.
    pub ascent: f32,
    /// Distance from the baseline to the bottom of the line, negative.
    pub descent: f32,
    /// Recommended extra line gap.
    pub line_gap: f32,
}

/// The face a request selected, without exposing its parsed outlines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedFaceInfo {
    /// The family display name.
    pub family_name: String,
    /// The face name from the descriptor.
    pub face_name: String,
    /// The selected weight.
    pub weight: FontWeight,
    /// Whether the selected face is italic.
    pub italic: bool,
    /// The face asset reference.
    pub asset_id: String,
}

struct LoadedFace {
    def: FontFaceDef,
    font: Rc<LoadedFont>,
}

/// One parsed face file, kept together with the bytes a shaper needs.
struct LoadedFont {
    font: FontVec,
    bytes: Rc<Vec<u8>>,
}

struct LoadedFamily {
    def: FontFamilyDef,
    faces: Vec<Rc<LoadedFace>>,
}

#[derive(Default)]
struct RegistryCache {
    families: HashMap<String, Option<Rc<LoadedFamily>>>,
    fonts: HashMap<String, Option<Rc<LoadedFont>>>,
    display_index: Option<HashMap<String, String>>,
    defaults: Option<Vec<Rc<LoadedFamily>>>,
    chains: HashMap<FontFace, Option<Rc<Vec<Rc<LoadedFace>>>>>,
    shapes: HashMap<(String, u16, String), Option<Vec<ShapedGlyph>>>,
}

/// A parsed font set that resolves faces and measures or rasterises glyphs.
pub struct FontRegistry {
    source: Box<dyn FontSource>,
    cache: RefCell<RegistryCache>,
}

impl fmt::Debug for FontRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cache = self.cache.borrow();
        formatter
            .debug_struct("FontRegistry")
            .field("source", &self.source)
            .field("families", &cache.families.len())
            .field("faces", &cache.fonts.len())
            .finish_non_exhaustive()
    }
}

impl FontRegistry {
    /// Creates an empty registry over `source`.
    pub fn new(source: Box<dyn FontSource>) -> Self {
        Self {
            source,
            cache: RefCell::new(RegistryCache::default()),
        }
    }

    /// The source this registry reads from.
    pub fn source(&self) -> &dyn FontSource {
        self.source.as_ref()
    }

    /// Resolves the face a request selects, loading the family if needed.
    pub fn resolve(&self, request: &FontFace) -> Option<ResolvedFaceInfo> {
        let family = self.resolve_family(&request.family)?;
        let face = ordered_faces(&family, request).into_iter().next()?;
        Some(ResolvedFaceInfo {
            family_name: family.def.name.clone(),
            face_name: face.def.name.clone(),
            weight: face.def.weight,
            italic: face.def.italic,
            asset_id: face.def.asset_id.clone(),
        })
    }

    /// The advance width of one cluster, or `None` when no face has every
    /// character.
    ///
    /// This is the per-character fallback: one advance per character plus pair
    /// kerning when consecutive characters resolve to the same face. Ligature
    /// text should use [`FontRegistry::shaped_advance`], which measures the
    /// substituted glyph sequence.
    pub fn advance(&self, cluster: &str, request: &FontFace, size: f32) -> Option<f32> {
        if cluster.is_empty() {
            return Some(0.0);
        }
        let chain = self.face_chain(request)?;
        let size = sanitize_size(size);
        let mut total = 0.0;
        let mut previous: Option<(usize, GlyphId)> = None;
        for character in cluster.chars() {
            let index = chain
                .iter()
                .position(|face| face.font.font.glyph_id(character) != GlyphId(0))?;
            let scaled = chain[index].font.font.as_scaled(PxScale::from(size));
            let glyph = scaled.glyph_id(character);
            total += scaled.h_advance(glyph);
            if let Some((previous_index, previous_glyph)) = previous
                && previous_index == index
            {
                total += scaled.kern(previous_glyph, glyph);
            }
            previous = Some((index, glyph));
        }
        Some(total)
    }

    /// The advance of one character, or `None` when no face has it.
    pub fn advance_char(&self, character: char, request: &FontFace, size: f32) -> Option<f32> {
        let mut text = String::with_capacity(4);
        text.push(character);
        self.advance(&text, request, size)
    }

    /// The vertical metrics of the selected face.
    pub fn vertical_metrics(&self, request: &FontFace, size: f32) -> Option<FontVerticalMetrics> {
        let chain = self.face_chain(request)?;
        let face = chain.first()?;
        let size = sanitize_size(size);
        let scaled = face.font.font.as_scaled(PxScale::from(size));
        Some(FontVerticalMetrics {
            ascent: scaled.ascent(),
            descent: scaled.descent(),
            line_gap: scaled.line_gap(),
        })
    }

    /// Rasterises one character, trying each face in the fallback chain.
    ///
    /// `None` means no face has a drawable outline for the character; a space
    /// therefore returns `None` while still advancing the layout.
    pub fn rasterize(
        &self,
        character: char,
        request: &FontFace,
        size: f32,
    ) -> Option<RasterizedGlyph> {
        let chain = self.face_chain(request)?;
        let size = sanitize_size(size);
        for face in chain.iter() {
            let font = face.font.font.as_scaled(PxScale::from(size));
            let glyph = font.scaled_glyph(character);
            if glyph.id == GlyphId(0) {
                continue;
            }
            if let Some(raster) = rasterize_glyph_id(&font, glyph.id) {
                return Some(raster);
            }
        }
        None
    }

    /// Shapes one run with the selected face of `request`.
    ///
    /// The run is shaped only when the selected face maps every character to
    /// a glyph; otherwise the caller falls back to per-character placement
    /// across the face chain, which is what makes fallback faces work. The
    /// result carries GSUB-substituted glyph ids (ligatures included), their
    /// pixel advances and the byte cluster each came from.
    pub fn shape(&self, text: &str, request: &FontFace, size: f32) -> Option<Vec<ShapedGlyph>> {
        if text.is_empty() {
            return Some(Vec::new());
        }
        let chain = self.face_chain(request)?;
        let face = chain.first()?;
        let size = sanitize_size(size);
        let key = (
            face.def.asset_id.clone(),
            quantise_key(size),
            text.to_owned(),
        );
        if let Some(cached) = self.cache.borrow().shapes.get(&key) {
            return cached.clone();
        }
        let shaped = shape_with_face(&face.font, text, size);
        let mut cache = self.cache.borrow_mut();
        if cache.shapes.len() >= SHAPE_CACHE_LIMIT {
            cache.shapes.clear();
        }
        cache.shapes.insert(key, shaped.clone());
        shaped
    }

    /// The summed advance of one shaped run.
    ///
    /// `None` means the selected face cannot shape the whole run, so the
    /// caller measures it per character instead.
    pub fn shaped_advance(&self, text: &str, request: &FontFace, size: f32) -> Option<f32> {
        let shaped = self.shape(text, request, size)?;
        Some(shaped.iter().map(|glyph| glyph.advance).sum())
    }

    /// Rasterises a glyph id produced by [`FontRegistry::shape`].
    ///
    /// Only the face that shaped the run is consulted: glyph ids are
    /// face-local, so falling through to another face would draw a different
    /// outline. `None` when the face has no drawable outline for the id.
    pub fn rasterize_glyph(
        &self,
        glyph_id: u32,
        request: &FontFace,
        size: f32,
    ) -> Option<RasterizedGlyph> {
        if glyph_id > u32::from(u16::MAX) {
            return None;
        }
        let chain = self.face_chain(request)?;
        let face = chain.first()?;
        let size = sanitize_size(size);
        let font = face.font.font.as_scaled(PxScale::from(size));
        rasterize_glyph_id(&font, GlyphId(glyph_id as u16))
    }

    /// Whether the default chain resolves at least one usable family.
    pub fn has_fonts(&self) -> bool {
        !self.default_families().is_empty()
    }

    /// The display name of the first default family.
    pub fn default_family_name(&self) -> Option<String> {
        self.default_families()
            .first()
            .map(|family| family.def.name.clone())
    }

    fn default_families(&self) -> Vec<Rc<LoadedFamily>> {
        if let Some(defaults) = self.cache.borrow().defaults.clone() {
            return defaults;
        }
        let mut families = Vec::new();
        for stem in DEFAULT_FAMILY_CHAIN {
            if let Some(family) = self.family_by_stem(stem) {
                families.push(family);
            }
        }
        self.cache.borrow_mut().defaults = Some(families.clone());
        families
    }

    fn face_chain(&self, request: &FontFace) -> Option<Rc<Vec<Rc<LoadedFace>>>> {
        if let Some(cached) = self.cache.borrow().chains.get(request) {
            return cached.clone();
        }
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        let mut push_family = |family: &Rc<LoadedFamily>, chain: &mut Vec<Rc<LoadedFace>>| {
            for face in ordered_faces(family, request) {
                if seen.insert(face.def.asset_id.clone()) {
                    chain.push(Rc::clone(face));
                }
            }
        };
        if let Some(family) = self.resolve_family(&request.family) {
            push_family(&family, &mut chain);
            if family.def.load_strategy == FontLoadStrategy::FamilyFallback {
                let defaults = self.default_families();
                for fallback in defaults {
                    if std::ptr::eq(Rc::as_ptr(&fallback), Rc::as_ptr(&family)) {
                        continue;
                    }
                    push_family(&fallback, &mut chain);
                }
            }
        }
        let chain = if chain.is_empty() {
            None
        } else {
            Some(Rc::new(chain))
        };
        self.cache
            .borrow_mut()
            .chains
            .insert(request.clone(), chain.clone());
        chain
    }

    fn resolve_family(&self, family: &FontFamily) -> Option<Rc<LoadedFamily>> {
        let first_default = || self.default_families().into_iter().next();
        match family {
            FontFamily::Default => first_default(),
            FontFamily::Named(text) => {
                for alternative in text.split(',') {
                    let alternative = alternative.trim();
                    if alternative.is_empty() {
                        continue;
                    }
                    if let Some(stem) = family_stem_from_uri(alternative) {
                        if let Some(family) = self.family_by_stem(&stem) {
                            return Some(family);
                        }
                        continue;
                    }
                    if alternative.contains("://") {
                        if let Some(family) = self.family_by_reference(alternative) {
                            return Some(family);
                        }
                        continue;
                    }
                    if let Some(family) = self.family_for_name(alternative) {
                        return Some(family);
                    }
                }
                first_default()
            }
        }
    }

    fn family_for_name(&self, name: &str) -> Option<Rc<LoadedFamily>> {
        let mut candidates = Vec::new();
        candidates.push(name.to_owned());
        let compact: String = name.chars().filter(|c| !c.is_whitespace()).collect();
        if compact != name {
            candidates.push(compact.clone());
        }
        let alphanumeric: String = compact
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        if alphanumeric != compact && !alphanumeric.is_empty() {
            candidates.push(alphanumeric);
        }
        for candidate in candidates {
            if let Some(family) = self.family_by_stem(&candidate) {
                return Some(family);
            }
        }
        let index = self.display_index();
        let key = name.trim().to_ascii_lowercase();
        let stem = index.get(&key)?;
        self.family_by_stem(stem)
    }

    fn display_index(&self) -> HashMap<String, String> {
        if let Some(index) = self.cache.borrow().display_index.clone() {
            return index;
        }
        let mut index = HashMap::new();
        for stem in self.source.family_stems() {
            index
                .entry(stem.to_ascii_lowercase())
                .or_insert(stem.clone());
            if let Some(family) = self.family_by_stem(&stem) {
                index
                    .entry(family.def.name.to_ascii_lowercase())
                    .or_insert_with(|| stem.clone());
            }
        }
        self.cache.borrow_mut().display_index = Some(index.clone());
        index
    }

    /// Loads a family descriptor at an arbitrary `rbxasset://` reference.
    ///
    /// Builder Icons ships its descriptor beside the face at
    /// `rbxasset://LuaPackages/.../BuilderIcons.json`, not under
    /// `fonts/families/`, so a `FontFace` names that exact reference.
    fn family_by_reference(&self, reference: &str) -> Option<Rc<LoadedFamily>> {
        let key = format!("uri:{}", reference.to_ascii_lowercase());
        if let Some(cached) = self.cache.borrow().families.get(&key) {
            return cached.clone();
        }
        let lowered = reference.to_ascii_lowercase();
        let loaded = if lowered.ends_with(".json") {
            self.source
                .read(reference)
                .and_then(|bytes| FontFamilyDef::parse(&bytes).ok())
                .and_then(|def| self.load_family(def))
        } else {
            None
        };
        self.cache.borrow_mut().families.insert(key, loaded.clone());
        loaded
    }

    fn family_by_stem(&self, stem: &str) -> Option<Rc<LoadedFamily>> {
        let key = stem.to_ascii_lowercase();
        if let Some(cached) = self.cache.borrow().families.get(&key) {
            return cached.clone();
        }
        let reference = format!("{FAMILY_URI_PREFIX}{stem}.json");
        let loaded = self
            .source
            .read(&reference)
            .and_then(|bytes| FontFamilyDef::parse(&bytes).ok())
            .and_then(|def| self.load_family(def));
        self.cache.borrow_mut().families.insert(key, loaded.clone());
        loaded
    }

    fn load_family(&self, def: FontFamilyDef) -> Option<Rc<LoadedFamily>> {
        let mut faces = Vec::new();
        for face in &def.faces {
            if let Some(loaded) = self.load_face(face) {
                faces.push(loaded);
            }
        }
        if faces.is_empty() {
            return None;
        }
        Some(Rc::new(LoadedFamily { def, faces }))
    }

    fn load_face(&self, def: &FontFaceDef) -> Option<Rc<LoadedFace>> {
        let font = self.load_font(&def.asset_id)?;
        Some(Rc::new(LoadedFace {
            def: def.clone(),
            font,
        }))
    }

    /// Parses and caches one font file.
    ///
    /// Several face descriptors may share one file with different declared
    /// weights (the family format allows it), so the cache holds the parsed
    /// outlines and each descriptor keeps its own metadata. The bytes stay
    /// alive because the shaper parses them on demand.
    fn load_font(&self, asset_id: &str) -> Option<Rc<LoadedFont>> {
        if let Some(cached) = self.cache.borrow().fonts.get(asset_id) {
            return cached.clone();
        }
        let loaded = self
            .source
            .read(asset_id)
            .filter(|bytes| bytes.len() <= MAX_FACE_BYTES)
            .and_then(|bytes| {
                let parsed = FontVec::try_from_vec(bytes.clone()).ok()?;
                Some(Rc::new(LoadedFont {
                    font: parsed,
                    bytes: Rc::new(bytes),
                }))
            });
        self.cache
            .borrow_mut()
            .fonts
            .insert(asset_id.to_owned(), loaded.clone());
        loaded
    }
}

/// The largest number of shaped runs kept per registry.
const SHAPE_CACHE_LIMIT: usize = 512;

/// Quantises a pixel size to sixteenths for the shape cache key.
fn quantise_key(size: f32) -> u16 {
    if !size.is_finite() || size <= 1.0 {
        return 16;
    }
    (size * 16.0).round().clamp(16.0, f32::from(u16::MAX)) as u16
}

/// Shapes `text` with one face, or returns `None` when the face cannot cover
/// every character.
fn shape_with_face(face: &LoadedFont, text: &str, size: f32) -> Option<Vec<ShapedGlyph>> {
    for character in text.chars() {
        if face.font.glyph_id(character) == GlyphId(0) {
            return None;
        }
    }
    let shaper = rustybuzz::Face::from_slice(&face.bytes, 0)?;
    // `TextSize` is a line height, so one requested pixel maps to
    // `1 / (ascender - descender)` font units. `ab_glyph` already uses the
    // same scale for advances and rasterisation; shaping must share it or a
    // run's substituted advances disagree with its glyphs (BuilderSans has a
    // line height of 1.26 em).
    let line_height = i32::from(shaper.ascender()) - i32::from(shaper.descender());
    if line_height <= 0 {
        return None;
    }
    let mut buffer = rustybuzz::UnicodeBuffer::new();
    buffer.push_str(text);
    buffer.set_direction(rustybuzz::Direction::LeftToRight);
    let features = [
        rustybuzz::Feature::new(ttf_parser::Tag::from_bytes(b"liga"), 1, ..),
        rustybuzz::Feature::new(ttf_parser::Tag::from_bytes(b"rlig"), 1, ..),
    ];
    let shaped = rustybuzz::shape(&shaper, &features, buffer);
    let infos = shaped.glyph_infos();
    let positions = shaped.glyph_positions();
    let scale = size / line_height as f32;
    let mut glyphs = Vec::with_capacity(infos.len());
    for (info, position) in infos.iter().zip(positions.iter()) {
        glyphs.push(ShapedGlyph {
            glyph_id: info.glyph_id,
            advance: position.x_advance as f32 * scale,
            x_offset: position.x_offset as f32 * scale,
            y_offset: -(position.y_offset as f32) * scale,
            cluster: info.cluster,
        });
    }
    Some(glyphs)
}

/// Rasterises one glyph id of one scaled face.
fn rasterize_glyph_id(
    font: &ab_glyph::PxScaleFont<&FontVec>,
    id: GlyphId,
) -> Option<RasterizedGlyph> {
    let glyph = id.with_scale(font.scale());
    let advance = font.h_advance(id);
    let outlined = font.outline_glyph(glyph)?;
    let bounds = outlined.px_bounds();
    let width = bounds.width().max(0.0).round() as u32;
    let height = bounds.height().max(0.0).round() as u32;
    if width == 0 || height == 0 {
        return None;
    }
    let mut coverage = vec![0_u8; (width as usize) * (height as usize)];
    outlined.draw(|x, y, value| {
        if x < width && y < height {
            coverage[(y as usize) * (width as usize) + (x as usize)] =
                (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    });
    Some(RasterizedGlyph {
        width,
        height,
        left: bounds.min.x as i32,
        top: bounds.min.y as i32,
        advance,
        coverage,
    })
}

fn ordered_faces<'a>(family: &'a LoadedFamily, request: &FontFace) -> Vec<&'a Rc<LoadedFace>> {
    let mut indexed: Vec<(usize, &Rc<LoadedFace>)> = family.faces.iter().enumerate().collect();
    indexed.sort_by_key(|(index, face)| {
        (
            u8::from(face.def.italic != request.italic),
            u16::abs_diff(face.def.weight.0, request.weight.0),
            std::cmp::Reverse(face.def.weight.0),
            *index,
        )
    });
    indexed.into_iter().map(|(_, face)| face).collect()
}

fn family_stem_from_uri(reference: &str) -> Option<String> {
    let lowered = reference.to_ascii_lowercase();
    if !lowered.starts_with(FAMILY_URI_PREFIX) {
        return None;
    }
    let rest = &reference[FAMILY_URI_PREFIX.len()..];
    let rest = rest
        .strip_suffix(".json")
        .or_else(|| rest.strip_suffix(".JSON"))?;
    let decoded = percent_decode(rest)?;
    if decoded.is_empty() || decoded.contains(['/', '\\', '\0']) {
        return None;
    }
    Some(decoded)
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = (*bytes.get(index + 1)? as char).to_digit(16)?;
            let low = (*bytes.get(index + 2)? as char).to_digit(16)?;
            out.push(((high << 4) | low) as u8);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn sanitize_size(size: f32) -> f32 {
    if size.is_finite() && size > 0.0 {
        size
    } else {
        DEFAULT_FONT_SIZE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::TextProps;
    use crate::rich_text::TextStyle;
    use crate::text::{FontMetrics, TextLayout};
    use rbx_math::Vector2;

    const REGULAR: &[u8] = include_bytes!("../testdata/OpenTestSans-Regular.ttf");
    const BOLD: &[u8] = include_bytes!("../testdata/OpenTestSans-Bold.ttf");
    const LIGATURE: &[u8] = include_bytes!("../testdata/OpenTestSans-Ligature.ttf");
    const LIGATURE_FAMILY: &str = r#"{
        "name": "Open Test Ligature",
        "loadStrategy": "sameFamilyOnly",
        "faces": [
            {"name": "Regular", "weight": 400, "style": "normal",
             "assetId": "rbxasset://fonts/OpenTestSans-Ligature.ttf"}
        ]
    }"#;
    /// A full `rbxasset://` descriptor reference, like Builder Icons names.
    const LIGATURE_REFERENCE: &str =
        "rbxasset://LuaPackages/OpenTestLigature/OpenTestLigature.json";

    #[derive(Debug)]
    struct LigatureSource;

    impl FontSource for LigatureSource {
        fn read(&self, reference: &str) -> Option<Vec<u8>> {
            if reference.eq_ignore_ascii_case(LIGATURE_REFERENCE) {
                return Some(LIGATURE_FAMILY.as_bytes().to_vec());
            }
            if reference.ends_with("OpenTestSans-Ligature.ttf") {
                return Some(LIGATURE.to_vec());
            }
            None
        }
    }
    const FAMILY: &str = r#"{
        "name": "Open Test Sans",
        "faces": [
            {"name": "Regular", "weight": 400, "style": "normal",
             "assetId": "rbxasset://fonts/OpenTestSans-Regular.ttf"},
            {"name": "Bold", "weight": 700, "style": "normal",
             "assetId": "rbxasset://fonts/OpenTestSans-Bold.ttf"},
            {"name": "Italic", "weight": 400, "style": "italic",
             "assetId": "rbxasset://fonts/OpenTestSans-Regular.ttf"}
        ]
    }"#;

    #[derive(Debug)]
    struct TestSource {
        family: String,
        family_reference: String,
        family_stem: String,
    }

    impl TestSource {
        fn new() -> Self {
            Self {
                family: FAMILY.to_owned(),
                family_reference: "rbxasset://fonts/families/OpenTestSans.json".to_owned(),
                family_stem: "OpenTestSans".to_owned(),
            }
        }
    }

    impl FontSource for TestSource {
        fn read(&self, reference: &str) -> Option<Vec<u8>> {
            if reference.eq_ignore_ascii_case(&self.family_reference) {
                return Some(self.family.as_bytes().to_vec());
            }
            if reference.ends_with("OpenTestSans-Regular.ttf") {
                return Some(REGULAR.to_vec());
            }
            if reference.ends_with("OpenTestSans-Bold.ttf") {
                return Some(BOLD.to_vec());
            }
            None
        }

        fn family_stems(&self) -> Vec<String> {
            vec![self.family_stem.clone()]
        }
    }

    fn registry() -> FontRegistry {
        FontRegistry::new(Box::new(TestSource::new()))
    }

    fn face(family: &str, weight: FontWeight, italic: bool) -> FontFace {
        FontFace {
            family: FontFamily::Named(family.to_owned()),
            weight,
            italic,
        }
    }

    fn direct_advance(bytes: &[u8], text: &str, size: f32) -> f32 {
        let font = FontVec::try_from_vec(bytes.to_vec()).expect("font");
        let scaled = font.as_scaled(PxScale::from(size));
        let mut total = 0.0;
        let mut previous = None;
        for character in text.chars() {
            let glyph = scaled.glyph_id(character);
            total += scaled.h_advance(glyph);
            if let Some(previous) = previous {
                total += scaled.kern(previous, glyph);
            }
            previous = Some(glyph);
        }
        total
    }

    #[test]
    fn family_json_parses_faces_and_strategy() {
        let family = FontFamilyDef::parse(FAMILY.as_bytes()).expect("family");
        assert_eq!(family.name, "Open Test Sans");
        assert_eq!(family.load_strategy, FontLoadStrategy::FamilyFallback);
        assert_eq!(family.faces.len(), 3);
        assert_eq!(family.faces[0].name, "Regular");
        assert_eq!(family.faces[0].weight, FontWeight::REGULAR);
        assert!(!family.faces[0].italic);
        assert!(family.faces[2].italic);

        let icons = br#"{"name":"Builder Icons","loadStrategy":"sameFamilyOnly","faces":[
            {"name":"Regular","weight":400,"style":"normal","assetId":"rbxasset://LuaPackages/icon.ttf"}
        ]}"#;
        let icons = FontFamilyDef::parse(icons).expect("icons");
        assert_eq!(icons.load_strategy, FontLoadStrategy::SameFamilyOnly);
    }

    #[test]
    fn family_json_skips_unusable_faces_and_rejects_empty_families() {
        let bytes = br#"{"name":"X","faces":[
            {"name":"A","assetId":""},
            {"name":"B","assetId":"rbxasset://fonts/x.ttf","style":"sideways"},
            {"name":"C","weight":0,"assetId":"rbxasset://fonts/y.ttf"}
        ]}"#;
        let family = FontFamilyDef::parse(bytes).expect("family");
        assert_eq!(family.faces.len(), 1);
        assert_eq!(family.faces[0].weight, FontWeight::REGULAR);
        assert!(FontFamilyDef::parse(br#"{"name":"X","faces":[]}"#).is_err());
        assert!(FontFamilyDef::parse(br#"{"faces":[]}"#).is_err());
        assert!(FontFamilyDef::parse(b"not json").is_err());
    }

    #[test]
    fn weight_and_style_select_the_nearest_face() {
        let registry = registry();
        let uri = "rbxasset://fonts/families/OpenTestSans.json";
        let regular = registry
            .resolve(&face(uri, FontWeight::REGULAR, false))
            .expect("regular");
        assert_eq!(regular.face_name, "Regular");
        assert_eq!(regular.family_name, "Open Test Sans");
        let bold = registry
            .resolve(&face(uri, FontWeight::HEAVY, false))
            .expect("bold");
        assert_eq!(bold.face_name, "Bold");
        let italic = registry
            .resolve(&face(uri, FontWeight::REGULAR, true))
            .expect("italic");
        assert_eq!(italic.face_name, "Italic");
        // An upright request never picks the italic face when upright faces
        // exist, even at a closer weight.
        let mixed = registry
            .resolve(&face(uri, FontWeight::MEDIUM, false))
            .expect("mixed");
        assert_eq!(mixed.face_name, "Regular");
    }

    #[test]
    fn display_name_and_comma_alternatives_resolve() {
        let registry = registry();
        let by_display = registry
            .resolve(&face("Open Test Sans", FontWeight::REGULAR, false))
            .expect("display");
        assert_eq!(by_display.face_name, "Regular");
        let alternatives = registry
            .resolve(&face(
                "NoSuchFamily, rbxasset://fonts/families/OpenTestSans.json",
                FontWeight::BOLD,
                false,
            ))
            .expect("alternative");
        assert_eq!(alternatives.face_name, "Bold");
    }

    #[derive(Debug)]
    struct BuilderSource;

    impl FontSource for BuilderSource {
        fn read(&self, reference: &str) -> Option<Vec<u8>> {
            if reference.eq_ignore_ascii_case("rbxasset://fonts/families/BuilderSans.json") {
                return Some(FAMILY.as_bytes().to_vec());
            }
            if reference.ends_with("OpenTestSans-Regular.ttf") {
                return Some(REGULAR.to_vec());
            }
            if reference.ends_with("OpenTestSans-Bold.ttf") {
                return Some(BOLD.to_vec());
            }
            None
        }

        fn family_stems(&self) -> Vec<String> {
            vec!["BuilderSans".to_owned()]
        }
    }

    #[test]
    fn default_chain_uses_the_source_family() {
        let registry = FontRegistry::new(Box::new(BuilderSource));
        let resolved = registry
            .resolve(&FontFace::default())
            .expect("default family");
        assert_eq!(resolved.family_name, "Open Test Sans");
        assert_eq!(resolved.face_name, "Regular");
    }

    #[test]
    fn advances_match_direct_ab_glyph_metrics() {
        let registry = registry();
        let uri = "rbxasset://fonts/families/OpenTestSans.json";
        let regular = face(uri, FontWeight::REGULAR, false);
        let bold = face(uri, FontWeight::BOLD, false);
        assert_eq!(
            registry.advance("AV", &regular, 32.0).expect("regular"),
            direct_advance(REGULAR, "AV", 32.0)
        );
        assert_eq!(
            registry.advance("Hello", &bold, 24.0).expect("bold"),
            direct_advance(BOLD, "Hello", 24.0)
        );
        assert_eq!(registry.advance("", &regular, 32.0), Some(0.0));
        // A character no face covers reports no advance instead of inventing
        // one.
        assert_eq!(registry.advance("\u{4e00}", &regular, 32.0), None);
    }

    #[test]
    fn advance_scales_hmtx_by_the_line_height_exactly_once() {
        let registry = registry();
        let face_request = face(
            "rbxasset://fonts/families/OpenTestSans.json",
            FontWeight::REGULAR,
            false,
        );
        let parsed = ttf_parser::Face::parse(REGULAR, 0).expect("the test face parses");
        // `TextSize` is a line height: one requested pixel is
        // `1 / (ascender - descender)` font units, matching the shaping and
        // rasterisation scales.
        let line_height = f32::from(parsed.ascender()) - f32::from(parsed.descender());
        assert!(line_height > 0.0);
        for character in ['A', 'e', '.'] {
            let Some(glyph) = parsed.glyph_index(character) else {
                continue;
            };
            let Some(units) = parsed.glyph_hor_advance(glyph) else {
                continue;
            };
            let units = f32::from(units);
            for size in [8.0, 14.0, 20.16] {
                let expected = units / line_height * size;
                let measured = registry
                    .advance_char(character, &face_request, size)
                    .expect("covered character");
                assert!(
                    (measured - expected).abs() < 1e-4,
                    "{character:?} at {size}: {measured} != {expected}"
                );
                // The requested size is the em size: doubling it doubles the
                // advance, so no caller may apply the size a second time.
                let doubled = registry
                    .advance_char(character, &face_request, size * 2.0)
                    .expect("covered character");
                assert!((doubled - measured * 2.0).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn text_layout_and_registry_share_one_metric() {
        struct RegistryMetrics<'a>(&'a FontRegistry);

        impl FontMetrics for RegistryMetrics<'_> {
            fn advance(&self, cluster: &str, style: &TextStyle) -> f32 {
                self.0
                    .advance(cluster, &style.font, style.size.unwrap_or(32.0))
                    .unwrap_or(0.0)
            }
        }

        let registry = registry();
        let face = face(
            "rbxasset://fonts/families/OpenTestSans.json",
            FontWeight::REGULAR,
            false,
        );
        let props = TextProps {
            text: "AV Hello".to_owned(),
            font: face.clone(),
            text_size: 32.0,
            ..TextProps::default()
        };
        let layout = TextLayout::compute(
            &props,
            Vector2::new(1000.0, 1000.0),
            None,
            false,
            &RegistryMetrics(&registry),
        );
        let expected = registry.advance("AV Hello", &face, 32.0).expect("advance");
        assert!((layout.text_bounds.x - expected).abs() < 1e-3);
        assert!(!layout.lines.is_empty());
    }

    #[test]
    fn rasterize_returns_coverage_for_a_covered_character() {
        let registry = registry();
        let face = face(
            "rbxasset://fonts/families/OpenTestSans.json",
            FontWeight::REGULAR,
            false,
        );
        let glyph = registry.rasterize('A', &face, 32.0).expect("glyph");
        assert!(glyph.width > 0 && glyph.height > 0);
        assert_eq!(
            glyph.coverage.len(),
            (glyph.width as usize) * (glyph.height as usize)
        );
        assert!(glyph.coverage.iter().any(|value| *value > 0));
        assert!(glyph.advance > 0.0);
        let metrics = registry.vertical_metrics(&face, 32.0).expect("metrics");
        assert!(metrics.ascent > 0.0);
        assert!(metrics.descent < 0.0);
        assert_eq!(registry.rasterize(' ', &face, 32.0), None);
    }

    #[test]
    fn shaping_substitutes_a_gsub_ligature() {
        let registry = FontRegistry::new(Box::new(LigatureSource));
        let face = FontFace {
            family: FontFamily::Named(LIGATURE_REFERENCE.to_owned()),
            weight: FontWeight::REGULAR,
            italic: false,
        };
        let resolved = registry
            .resolve(&face)
            .expect("a family descriptor at an arbitrary rbxasset URI resolves");
        assert_eq!(resolved.family_name, "Open Test Ligature");

        let per_char = registry.advance("Hello", &face, 100.0).expect("advance");
        let shaped = registry.shape("Hello", &face, 100.0).expect("shape");
        assert_eq!(shaped.len(), 1, "H e l l o is one ligature glyph");
        assert!(
            (shaped[0].advance - 90.0).abs() < 1e-4,
            "ligature advance is 900/1000 em at 100 px"
        );
        assert_eq!(shaped[0].cluster, 0);
        assert!(
            registry
                .shaped_advance("Hello", &face, 100.0)
                .expect("shaped advance")
                < per_char,
            "the substituted glyph is narrower than the five letters"
        );

        let glyph = registry
            .rasterize_glyph(shaped[0].glyph_id, &face, 100.0)
            .expect("the ligature glyph has an outline");
        assert!(glyph.width > 0 && glyph.height > 0);
        assert_eq!(glyph.coverage.len(), (glyph.width * glyph.height) as usize);

        assert!(
            registry.shape("Hello!", &face, 100.0).is_none(),
            "a character the face does not cover falls back to per-character placement"
        );
    }

    #[test]
    fn same_family_only_does_not_use_the_default_chain() {
        let source = TestSource {
            family: r#"{"name":"Icons","loadStrategy":"sameFamilyOnly","faces":[
                {"name":"Regular","weight":400,"style":"normal",
                 "assetId":"rbxasset://fonts/OpenTestSans-Regular.ttf"}
            ]}"#
            .to_owned(),
            family_reference: "rbxasset://fonts/families/Icons.json".to_owned(),
            family_stem: "Icons".to_owned(),
        };
        let registry = FontRegistry::new(Box::new(source));
        let resolved = registry
            .resolve(&face(
                "rbxasset://fonts/families/Icons.json",
                FontWeight::REGULAR,
                false,
            ))
            .expect("icons");
        assert_eq!(resolved.family_name, "Icons");
    }
}
